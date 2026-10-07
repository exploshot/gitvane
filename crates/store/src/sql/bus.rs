use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::{BusMessageId, BusMessageKind, BusProvenance, BusThreadId};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sql::error::{
    SqlTransactionError, sql_err, sql_failure, unwrap_transaction, write_transaction,
};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const SEND_OPERATION: &str = "store_insert_bus_outbox";
const CLAIM_OPERATION: &str = "store_claim_bus_delivery";
const ACK_OPERATION: &str = "store_ack_bus_delivery";
const RELEASE_OPERATION: &str = "store_release_bus_delivery";
const EXPIRE_OPERATION: &str = "store_expire_bus_leases";
const CONTEXT_OPERATION: &str = "store_bus_send_context";
const PAGE_OPERATION: &str = "store_bus_page";
const PENDING_OPERATION: &str = "store_bus_pending_delivery_sequences";
const RELEASE_HELD_OPERATION: &str = "store_release_held_bus_delivery";
const RETENTION_OPERATION: &str = "store_sweep_bus_retention";
const MAILBOX_OPERATION: &str = "store_set_bus_mailbox_mode";
const GRANT_OPERATION: &str = "store_grant_bus_thread";
const BIND_RUN_OPERATION: &str = "store_bind_bus_run";
const SESSION_OPERATION: &str = "store_sync_bus_session";
const BODY_SIZE_OPERATION: &str = "store_bus_delivery_body_size";
const GUI_PRINCIPAL_OPERATION: &str = "store_gui_bus_principal";
const REVIEW_BRIDGE_OPERATION: &str = "store_review_bus_bridge";
const READ_OPERATION: &str = "store_read_bus_delivery";
const RUN_INBOX_OPERATION: &str = "store_run_bus_inbox";
const GUI_ACK_OPERATION: &str = "store_ack_gui_bus_delivery";
const GUI_PRINCIPAL_ID: &str = "gui-human";
const REVIEW_REFERENCE_MAX_BYTES: usize = 512;
const GUI_MAILBOX_PENDING_CAP: i64 = 50;
const REVIEW_PRINCIPAL_PREFIX: &str = "review-principal-";
const REVIEW_THREAD_PREFIX: &str = "review-thread-";
const SESSION_PRINCIPAL_PREFIX: &str = "agent-session-";
const RETIRED_RECIPIENT_REASON: &str = "recipient_retired";
const MAILBOX_REFUSAL_REASON: &str = "mailbox_refused";
const BOUND_RUN_ROWS: usize = 1;
const RETENTION_CURSOR_ROW_COUNT: usize = 1;
const INVALID_TIMESTAMP: &str = "bus timestamp or lease is invalid";
const INVALID_DELIVERY_RECEIPT: &str = "stored bus delivery receipt is invalid";
const INVALID_RETENTION_CURSOR: &str = "stored bus retention cursor is invalid";
const ONE: i64 = 1;
const ABSENT_PARENT_LENGTH: u64 = u64::MAX;
const CLOCK_SINGLETON: i32 = 1;
const RETENTION_CURSOR_SINGLETON: i32 = 1;
const RETENTION_CURSOR_START_SENT_AT_MS: i64 = i64::MIN;
const RETENTION_CURSOR_START_SEQ: i64 = 0;
const RETENTION_SCAN_PHASE: &str = "scan";
const RETENTION_DELETE_PHASE: &str = "delete";
const RETENTION_ELIGIBLE: i32 = 1;
const RETENTION_INELIGIBLE: i32 = 0;
const RETENTION_RECEIPT_LOOKAHEAD: u32 = 1;
pub const BUS_DELIVERY_MAX_ATTEMPTS: u32 = 5;
pub(crate) const BUS_CLAIM_EXPIRY_BATCH_SIZE: u32 = 256;
pub const BUS_MESSAGE_MAX_BODY_BYTES: usize = 1_000_000;
pub const BUS_RETENTION_BATCH_SIZE: u32 = 256;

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

pub(crate) fn register_gui_human(connection: &mut SqliteConnection, now_ms: i64) -> Result<String> {
    diesel::sql_query("INSERT INTO bus_principals (id, kind, created_at_ms) VALUES (?, 'human', ?) ON CONFLICT(id) DO NOTHING")
        .bind::<Text, _>(GUI_PRINCIPAL_ID)
        .bind::<BigInt, _>(now_ms)
        .execute(connection)
        .map_err(sql_err(GUI_PRINCIPAL_OPERATION, SQL_DATABASE_SUBJECT))?;
    require_human(connection, GUI_PRINCIPAL_ID)?;
    diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES (?, 'accept', ?, ?) ON CONFLICT(principal_id) DO NOTHING")
        .bind::<Text, _>(GUI_PRINCIPAL_ID)
        .bind::<BigInt, _>(GUI_MAILBOX_PENDING_CAP)
        .bind::<BigInt, _>(now_ms)
        .execute(connection)
        .map_err(sql_err(GUI_PRINCIPAL_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(GUI_PRINCIPAL_ID.to_owned())
}

pub(crate) fn review_bridge(
    connection: &mut SqliteConnection,
    human_id: &str,
    review_ref: &str,
    now_ms: i64,
) -> Result<(String, String)> {
    require_human(connection, human_id)?;
    if review_ref.is_empty()
        || review_ref.len() > REVIEW_REFERENCE_MAX_BYTES
        || review_ref.chars().any(char::is_control)
    {
        return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
    }
    let digest = format!("{:x}", Sha256::digest(review_ref.as_bytes()));
    let principal_id = format!("{REVIEW_PRINCIPAL_PREFIX}{digest}");
    let thread_id = format!("{REVIEW_THREAD_PREFIX}{digest}");
    write_transaction(connection, REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        diesel::sql_query("INSERT INTO bus_principals (id, kind, created_at_ms) VALUES (?, 'review_thread', ?) ON CONFLICT(id) DO NOTHING")
            .bind::<Text, _>(&principal_id).bind::<BigInt, _>(now_ms).execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES (?, 'accept', ?, ?) ON CONFLICT(principal_id) DO NOTHING")
            .bind::<Text, _>(&principal_id).bind::<BigInt, _>(GUI_MAILBOX_PENDING_CAP).bind::<BigInt, _>(now_ms).execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::sql_query("INSERT INTO bus_threads (id, kind, review_ref, created_at_ms) VALUES (?, 'review', ?, ?) ON CONFLICT(id) DO NOTHING")
            .bind::<Text, _>(&thread_id).bind::<Text, _>(review_ref).bind::<BigInt, _>(now_ms).execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::sql_query("INSERT INTO bus_grants (sender_id, recipient_id, scope_kind, scope_id) VALUES (?, ?, 'thread', ?) ON CONFLICT(sender_id, recipient_id, scope_kind, scope_id) DO NOTHING")
            .bind::<Text, _>(&principal_id).bind::<Text, _>(human_id).bind::<Text, _>(&thread_id).execute(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        let principal = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals WHERE id = ? AND kind = 'review_thread' AND retired_at_ms IS NULL")
            .bind::<Text, _>(&principal_id).get_result::<CountRow>(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        let thread = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_threads WHERE id = ? AND kind = 'review' AND review_ref = ? AND closed_at_ms IS NULL")
            .bind::<Text, _>(&thread_id).bind::<Text, _>(review_ref).get_result::<CountRow>(connection)
            .map_err(sql_err(REVIEW_BRIDGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        if principal.count != ONE || thread.count != ONE {
            return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
        }
        Ok(())
    })?;
    Ok((principal_id, thread_id))
}

#[derive(QueryableByName)]
struct MailboxModeRow {
    #[diesel(sql_type = Text)]
    mode: String,
}

pub(crate) fn mailbox_mode(connection: &mut SqliteConnection, human_id: &str) -> Result<String> {
    require_human(connection, human_id)?;
    diesel::sql_query("SELECT mode FROM bus_mailboxes WHERE principal_id = ?")
        .bind::<Text, _>(human_id)
        .get_result::<MailboxModeRow>(connection)
        .optional()
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?
        .map(|row| row.mode)
        .ok_or(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
}

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct StoredBusMailbox {
    #[diesel(sql_type = Text)]
    pub principal_id: String,
    #[diesel(sql_type = Text)]
    pub kind: String,
    #[diesel(sql_type = Text)]
    pub mode: String,
    #[diesel(sql_type = BigInt)]
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct StoredBusMailboxRevision {
    #[diesel(sql_type = Text)]
    pub principal_id: String,
    #[diesel(sql_type = BigInt)]
    pub revision: i64,
}

pub(crate) fn run_mailbox_revisions(
    connection: &mut SqliteConnection,
    run_id: &str,
) -> Result<Vec<StoredBusMailboxRevision>> {
    diesel::sql_query("SELECT p.id AS principal_id, m.revision FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id JOIN agent_runs r ON r.run_id = p.run_id WHERE p.run_id = ? AND p.retired_at_ms IS NULL AND r.state NOT IN ('completed', 'failed', 'cancelled') AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id)) ORDER BY p.id")
        .bind::<Text, _>(run_id)
        .load(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn run_mailboxes(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
) -> Result<Vec<StoredBusMailbox>> {
    require_human(connection, human_id)?;
    diesel::sql_query("SELECT p.id AS principal_id, p.kind, m.mode, m.revision FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id JOIN agent_runs r ON r.run_id = p.run_id WHERE p.run_id = ? AND p.retired_at_ms IS NULL AND r.state NOT IN ('completed', 'failed', 'cancelled') AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id)) ORDER BY p.kind")
        .bind::<Text, _>(run_id)
        .load(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

pub(crate) fn sync_session_principal(
    connection: &mut SqliteConnection,
    run_id: &str,
    previous_session: Option<&str>,
    next_session: Option<&str>,
    terminal: bool,
    now_ms: i64,
) -> Result<()> {
    if previous_session != next_session || terminal {
        diesel::sql_query("UPDATE bus_deliveries SET state = 'refused', refusal_reason = ?, lease_owner = NULL, lease_fence = NULL, claimed_at_ms = NULL, leased_until_ms = NULL WHERE state IN ('pending', 'held', 'leased') AND recipient_id IN (SELECT id FROM bus_principals WHERE run_id = ? AND retired_at_ms IS NULL AND (kind = 'agent_session' OR (? = 1 AND kind = 'agent_run')))")
            .bind::<Text, _>(RETIRED_RECIPIENT_REASON)
            .bind::<Text, _>(run_id)
            .bind::<Integer, _>(i32::from(terminal))
            .execute(connection)
            .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    }
    if previous_session != next_session {
        diesel::sql_query("UPDATE bus_principals SET retired_at_ms = max(?, created_at_ms) WHERE run_id = ? AND kind = 'agent_session' AND retired_at_ms IS NULL")
            .bind::<BigInt, _>(now_ms)
            .bind::<Text, _>(run_id)
            .execute(connection)
            .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
        if let Some(session_id) = next_session {
            diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, session_id, repository_id, created_at_ms) SELECT ? || lower(hex(randomblob(16))), 'agent_session', run_id, ?, repository_id, ? FROM agent_runs WHERE run_id = ?")
                .bind::<Text, _>(SESSION_PRINCIPAL_PREFIX)
                .bind::<Text, _>(session_id)
                .bind::<BigInt, _>(now_ms)
                .bind::<Text, _>(run_id)
                .execute(connection)
                .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
            diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) SELECT id, 'accept', ?, ? FROM bus_principals WHERE run_id = ? AND kind = 'agent_session' AND session_id = ? AND retired_at_ms IS NULL")
                .bind::<BigInt, _>(GUI_MAILBOX_PENDING_CAP)
                .bind::<BigInt, _>(now_ms)
                .bind::<Text, _>(run_id)
                .bind::<Text, _>(session_id)
                .execute(connection)
                .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
        }
    }
    if terminal {
        diesel::sql_query("UPDATE bus_principals SET retired_at_ms = max(?, created_at_ms) WHERE run_id = ? AND retired_at_ms IS NULL AND kind IN ('agent_run', 'agent_session')")
            .bind::<BigInt, _>(now_ms)
            .bind::<Text, _>(run_id)
            .execute(connection)
            .map_err(sql_err(SESSION_OPERATION, SQL_DATABASE_SUBJECT))?;
    }
    Ok(())
}

pub(crate) fn ack_gui_delivery(
    connection: &mut SqliteConnection,
    human_id: &str,
    delivery_id: &str,
    claim_generation: u64,
    now_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let generation = i64::try_from(claim_generation)
        .map_err(|_| Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ? WHERE id = ? AND recipient_id = ? AND state = 'pending' AND claim_generation = ?")
        .bind::<BigInt, _>(now_ms).bind::<Text, _>(delivery_id)
        .bind::<Text, _>(human_id).bind::<BigInt, _>(generation)
        .execute(connection).map_err(sql_err(GUI_ACK_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
    }
}

#[derive(QueryableByName)]
struct ReadDeliveryRow {
    #[diesel(sql_type = Text)]
    delivery_id: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    message_id: String,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    sender_id: String,
    #[diesel(sql_type = Text)]
    provenance: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    attempts: i64,
    #[diesel(sql_type = BigInt)]
    claim_generation: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    leased_until_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    refusal_reason: Option<String>,
}

pub(crate) fn read_bus_delivery(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<(StoredBusDelivery, Option<String>)> {
    let row = diesel::sql_query("SELECT d.id AS delivery_id, m.seq, m.id AS message_id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms, d.recipient_id, d.state, d.attempts, d.claim_generation, d.leased_until_ms, d.acked_at_ms, d.refusal_reason FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.id = ? AND d.recipient_id = ? AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?)")
        .bind::<Text, _>(delivery_id).bind::<Text, _>(recipient_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<ReadDeliveryRow>(connection).optional()
        .map_err(sql_err(READ_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    validate_delivery_receipt(&row.state, row.acked_at_ms, READ_OPERATION)?;
    let refusal = row.refusal_reason;
    Ok((
        StoredBusDelivery {
            delivery_id: row.delivery_id,
            seq: row.seq,
            message_id: BusMessageId(row.message_id),
            thread_id: BusThreadId(row.thread_id),
            sender_id: row.sender_id,
            provenance: parse_provenance(&row.provenance)?,
            kind: parse_kind(&row.kind)?,
            body: row.body,
            sent_at_ms: row.sent_at_ms,
            recipient_id: row.recipient_id,
            state: row.state,
            attempts: u32::try_from(row.attempts)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            claim_generation: u64::try_from(row.claim_generation)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            leased_until_ms: row.leased_until_ms,
        },
        refusal,
    ))
}

#[derive(QueryableByName)]
struct SentMessageRow {
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    sender_id: String,
    #[diesel(sql_type = Text)]
    provenance: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
}

pub(crate) fn sent_bus_message(
    connection: &mut SqliteConnection,
    sender_id: &str,
    message_id: &str,
) -> Result<shared_types::agent_bus::BusMessage> {
    let row = diesel::sql_query("SELECT m.seq, m.id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms FROM bus_messages m WHERE m.id = ? AND m.sender_id = ? AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?)")
        .bind::<Text, _>(message_id).bind::<Text, _>(sender_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<SentMessageRow>(connection).optional()
        .map_err(sql_err(READ_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    Ok(shared_types::agent_bus::BusMessage {
        seq: row.seq,
        id: BusMessageId(row.id),
        thread_id: BusThreadId(row.thread_id),
        sender: shared_types::agent_bus::BusPrincipalId(row.sender_id),
        provenance: parse_provenance(&row.provenance)?,
        kind: parse_kind(&row.kind)?,
        body: row.body,
        sent_at_ms: row.sent_at_ms,
    })
}

#[derive(QueryableByName)]
struct ConversationReceiptRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    refusal_reason: Option<String>,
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
    pub deliveries: Vec<StoredBusConversationReceipt>,
}

pub(crate) fn gui_conversation_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    require_human(connection, human_id)?;
    let messages = diesel::sql_query("SELECT m.seq, m.id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms FROM bus_messages m WHERE m.seq > ? AND (m.sender_id = ? OR EXISTS (SELECT 1 FROM bus_deliveries d WHERE d.message_id = m.id AND d.recipient_id = ?)) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?) ORDER BY m.seq LIMIT ?")
        .bind::<BigInt, _>(after_seq)
        .bind::<Text, _>(human_id)
        .bind::<Text, _>(human_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .bind::<BigInt, _>(i64::from(limit))
        .load::<SentMessageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    conversation_rows(connection, human_id, messages)
}

pub(crate) fn gui_recent_conversation_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    limit: u32,
) -> Result<Vec<StoredBusConversationRow>> {
    require_human(connection, human_id)?;
    let messages = diesel::sql_query("SELECT m.seq, m.id, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms FROM bus_messages m WHERE (m.sender_id = ? OR EXISTS (SELECT 1 FROM bus_deliveries d WHERE d.message_id = m.id AND d.recipient_id = ?)) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?) ORDER BY m.seq DESC LIMIT ?")
        .bind::<Text, _>(human_id)
        .bind::<Text, _>(human_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .bind::<BigInt, _>(i64::from(limit))
        .load::<SentMessageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    conversation_rows(connection, human_id, messages)
}

fn conversation_rows(
    connection: &mut SqliteConnection,
    human_id: &str,
    messages: Vec<SentMessageRow>,
) -> Result<Vec<StoredBusConversationRow>> {
    messages
        .into_iter()
        .map(|row| {
            let deliveries = diesel::sql_query("SELECT id, recipient_id, state, acked_at_ms, refusal_reason FROM bus_deliveries WHERE message_id = ? AND (? = 1 OR recipient_id = ?) ORDER BY recipient_id")
                .bind::<Text, _>(&row.id)
                .bind::<Integer, _>(i32::from(row.sender_id == human_id))
                .bind::<Text, _>(human_id)
                .load::<ConversationReceiptRow>(connection)
                .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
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
            Ok(StoredBusConversationRow {
                message: shared_types::agent_bus::BusMessage {
                    seq: row.seq,
                    id: BusMessageId(row.id),
                    thread_id: BusThreadId(row.thread_id),
                    sender: shared_types::agent_bus::BusPrincipalId(row.sender_id),
                    provenance: parse_provenance(&row.provenance)?,
                    kind: parse_kind(&row.kind)?,
                    body: row.body,
                    sent_at_ms: row.sent_at_ms,
                },
                deliveries,
            })
        })
        .collect()
}

#[derive(QueryableByName)]
struct RunOwnerRow {
    #[diesel(sql_type = Text)]
    owner_instance_id: String,
}

#[derive(QueryableByName)]
struct BodySizeRow {
    #[diesel(sql_type = BigInt)]
    body_bytes: i64,
}

pub(crate) fn bus_delivery_body_bytes(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    delivery_id: &str,
) -> Result<usize> {
    let row = diesel::sql_query("SELECT length(CAST(m.body AS BLOB)) AS body_bytes FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.id = ? AND d.recipient_id = ? AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?)")
        .bind::<Text, _>(delivery_id)
        .bind::<Text, _>(recipient_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<BodySizeRow>(connection)
        .optional()
        .map_err(sql_err(BODY_SIZE_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
    usize::try_from(row.body_bytes)
        .map_err(|_| Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
}

pub(crate) fn bind_run_principal(
    connection: &mut SqliteConnection,
    run_id: &str,
    fence: u64,
) -> Result<StoredBusRunPrincipal> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    write_transaction(connection, BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let row = diesel::sql_query("SELECT owner_instance_id FROM agent_runs WHERE run_id = ? AND state = 'running' AND lease_fence = ? AND owner_instance_id IS NOT NULL")
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(fence)
        .get_result::<RunOwnerRow>(connection)
        .optional()
        .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::GrantDenied })?;
        let changed = diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, owner_instance, owner_fence, created_at_ms) SELECT run_id, 'agent_run', run_id, owner_instance_id, lease_fence, created_at_ms FROM agent_runs WHERE run_id = ? AND state = 'running' AND lease_fence = ? AND owner_instance_id = ? ON CONFLICT(id) DO UPDATE SET owner_instance = excluded.owner_instance, owner_fence = excluded.owner_fence, retired_at_ms = NULL WHERE bus_principals.kind = 'agent_run' AND bus_principals.run_id = excluded.run_id")
        .bind::<Text, _>(run_id)
        .bind::<BigInt, _>(fence)
        .bind::<Text, _>(&row.owner_instance_id)
        .execute(connection)
        .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        if changed != BOUND_RUN_ROWS {
            return Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied });
        }
        diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) SELECT id, 'accept', ?, created_at_ms FROM bus_principals WHERE id = ? AND kind = 'agent_run' AND retired_at_ms IS NULL ON CONFLICT(principal_id) DO NOTHING")
            .bind::<BigInt, _>(GUI_MAILBOX_PENDING_CAP)
            .bind::<Text, _>(run_id)
            .execute(connection)
            .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        diesel::sql_query("UPDATE bus_principals SET owner_instance = ?, owner_fence = ? WHERE run_id = ? AND kind = 'agent_session' AND retired_at_ms IS NULL AND session_id = (SELECT resume_session_id FROM agent_runs WHERE run_id = ?)")
        .bind::<Text, _>(&row.owner_instance_id)
        .bind::<BigInt, _>(fence)
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(run_id)
        .execute(connection)
        .map_err(sql_err(BIND_RUN_OPERATION, SQL_DATABASE_SUBJECT))?;
        Ok(StoredBusRunPrincipal {
            principal_id: run_id.to_owned(),
            owner_instance: row.owner_instance_id,
        })
    })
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

#[derive(QueryableByName)]
struct PendingSequenceRow {
    #[diesel(sql_type = BigInt)]
    message_seq: i64,
}

#[derive(QueryableByName)]
struct ClaimTimeRow {
    #[diesel(sql_type = Nullable<BigInt>)]
    claimed_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    leased_until_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct ClockRow {
    #[diesel(sql_type = BigInt)]
    last_seen_ms: i64,
}

#[derive(QueryableByName)]
struct OwnerRow {
    #[diesel(sql_type = Nullable<Text>)]
    owner_instance: Option<String>,
    #[diesel(sql_type = BigInt)]
    owner_fence: i64,
}

#[derive(QueryableByName)]
struct MessageKey {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = Text)]
    body_digest: String,
    #[diesel(sql_type = Nullable<Text>)]
    parent_message_id: Option<String>,
}

#[derive(QueryableByName)]
struct ClaimRow {
    #[diesel(sql_type = Text)]
    delivery_id: String,
    #[diesel(sql_type = Text)]
    message_id: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    sender_id: String,
    #[diesel(sql_type = Text)]
    provenance: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = BigInt)]
    attempts: i64,
    #[diesel(sql_type = BigInt)]
    claim_generation: i64,
}

#[derive(QueryableByName)]
struct PrincipalContextRow {
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<Text>)]
    run_group_id: Option<String>,
}

#[derive(QueryableByName)]
struct ThreadContextRow {
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<Text>)]
    repository_id: Option<String>,
}

#[derive(QueryableByName)]
struct ParentContextRow {
    #[diesel(sql_type = BigInt)]
    hop_count: i64,
}

#[derive(QueryableByName)]
struct RecipientContextRow {
    #[diesel(sql_type = Text)]
    recipient_kind: String,
    #[diesel(sql_type = Nullable<Text>)]
    run_group_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    mode: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    pending_cap: Option<i64>,
    #[diesel(sql_type = BigInt)]
    queued: i64,
    #[diesel(sql_type = BigInt)]
    grants: i64,
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct ExistingRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = Nullable<Text>)]
    parent_message_id: Option<String>,
}

#[derive(QueryableByName)]
struct RecipientIdRow {
    #[diesel(sql_type = Text)]
    recipient_id: String,
}

#[derive(QueryableByName)]
struct RetentionReceiptRow {
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct RetentionMessageReceiptRow {
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct RetentionDeliveryRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct RetentionCursorRow {
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
}

#[derive(QueryableByName)]
struct RetentionCandidateRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
}

#[derive(QueryableByName)]
struct RetentionCycleRow {
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    high_water_sent_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    high_water_seq: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    receipt_message_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    receipt_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    receipt_phase: Option<String>,
    #[diesel(sql_type = Integer)]
    receipt_eligible: i32,
}

#[derive(QueryableByName)]
struct RunIdRow {
    #[diesel(sql_type = Text)]
    run_id: String,
}

pub(crate) fn run_bus_page(
    connection: &mut SqliteConnection,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    let rows = diesel::sql_query("WITH eligible AS (SELECT d.id AS delivery_id, m.id AS message_id, m.thread_id, m.sender_id, m.kind, d.state, d.acked_at_ms, m.sent_at_ms, m.seq FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id JOIN bus_principals p ON p.id = d.recipient_id JOIN agent_runs r ON r.run_id = p.run_id WHERE r.run_id = ? AND r.state = 'running' AND r.owner_instance_id = ? AND r.lease_fence = ? AND p.owner_instance = r.owner_instance_id AND p.owner_fence = r.lease_fence AND p.retired_at_ms IS NULL AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id)) AND m.seq > ? AND d.state != 'held' AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?)), page_sequences AS (SELECT DISTINCT seq FROM eligible ORDER BY seq LIMIT ?) SELECT eligible.* FROM eligible JOIN page_sequences ON page_sequences.seq = eligible.seq ORDER BY eligible.seq, eligible.delivery_id")
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(owner_instance)
        .bind::<BigInt, _>(fence)
        .bind::<BigInt, _>(after_seq)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .bind::<BigInt, _>(i64::from(limit))
        .load::<PageRow>(connection)
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    rows.into_iter().map(stored_page_row).collect()
}

pub(crate) fn run_inbox_delivery_recipient(
    connection: &mut SqliteConnection,
    run_id: &str,
    owner_instance: &str,
    fence: u64,
    delivery_id: &str,
) -> Result<String> {
    let fence = i64::try_from(fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
    diesel::sql_query("SELECT p.id AS recipient_id FROM bus_deliveries d JOIN bus_principals p ON p.id = d.recipient_id JOIN agent_runs r ON r.run_id = p.run_id WHERE d.id = ? AND r.run_id = ? AND r.state = 'running' AND r.owner_instance_id = ? AND r.lease_fence = ? AND p.owner_instance = r.owner_instance_id AND p.owner_fence = r.lease_fence AND p.retired_at_ms IS NULL AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id)) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = d.message_id AND c.receipt_phase = ?)")
        .bind::<Text, _>(delivery_id)
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(owner_instance)
        .bind::<BigInt, _>(fence)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<RecipientIdRow>(connection)
        .optional()
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))?
        .map(|row| row.recipient_id)
        .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })
}

pub(crate) fn current_session_run_id(
    connection: &mut SqliteConnection,
    recipient_id: &str,
) -> Result<Option<String>> {
    diesel::sql_query("SELECT p.run_id FROM bus_principals p JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = ? AND p.kind = 'agent_session' AND p.session_id = r.resume_session_id AND p.retired_at_ms IS NULL AND r.state NOT IN ('completed', 'failed', 'cancelled')")
        .bind::<Text, _>(recipient_id)
        .get_result::<RunIdRow>(connection)
        .optional()
        .map(|row| row.map(|row| row.run_id))
        .map_err(sql_err(RUN_INBOX_OPERATION, SQL_DATABASE_SUBJECT))
}

#[derive(QueryableByName)]
struct RefusalRow {
    #[diesel(sql_type = Text)]
    recipient_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    refusal_reason: Option<String>,
}

fn refusal_receipts(
    connection: &mut SqliteConnection,
    message_id: &str,
) -> Result<Vec<StoredBusRefusalReceipt>> {
    let rows = diesel::sql_query("SELECT recipient_id, refusal_reason FROM bus_deliveries WHERE message_id = ? AND state = 'refused' ORDER BY recipient_id")
        .bind::<Text, _>(message_id)
        .load::<RefusalRow>(connection)
        .map_err(sql_err(SEND_OPERATION, SQL_DATABASE_SUBJECT))?;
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

fn ensure_bus_message_available(
    connection: &mut SqliteConnection,
    message_id: &str,
    operation: &'static str,
) -> Result<()> {
    let row = diesel::sql_query("SELECT EXISTS(SELECT 1 FROM bus_retention_cursor WHERE receipt_message_id = ? AND receipt_phase = ?) AS count")
        .bind::<Text, _>(message_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .get_result::<CountRow>(connection)
        .map_err(sql_err(operation, SQL_DATABASE_SUBJECT))?;
    if row.count != 0 {
        return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference });
    }
    Ok(())
}

#[derive(QueryableByName)]
struct PageRow {
    #[diesel(sql_type = Text)]
    delivery_id: String,
    #[diesel(sql_type = Text)]
    message_id: String,
    #[diesel(sql_type = Text)]
    thread_id: String,
    #[diesel(sql_type = Text)]
    sender_id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    acked_at_ms: Option<i64>,
    #[diesel(sql_type = BigInt)]
    sent_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
}

pub(crate) fn insert_bus_outbox(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    write_transaction(connection, SEND_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        insert_bus_outbox_in_transaction(connection, send)
    })
}

fn insert_bus_outbox_in_transaction(
    connection: &mut SqliteConnection,
    send: StoredBusSend,
) -> Result<StoredBusSendOutcome> {
    if send.body.len() > BUS_MESSAGE_MAX_BODY_BYTES {
        return Err(Error::AgentBus { reason: AgentBusRejection::BodyTooLarge });
    }
    if let Some(parent_message_id) = &send.parent_message_id {
        ensure_bus_message_available(connection, &parent_message_id.0, SEND_OPERATION)?;
    }
    let outcome = (|| -> core::result::Result<StoredBusSendOutcome, SqlTransactionError> {
        let digest = digest(&send);
        let existing = diesel::sql_query(
            "SELECT id, seq, thread_id, kind, body, body_digest, parent_message_id FROM bus_messages WHERE sender_id = ? AND idempotency_key = ?",
        )
        .bind::<Text, _>(&send.sender_id)
        .bind::<Text, _>(&send.idempotency_key)
        .get_result::<MessageKey>(connection)
        .optional()?;
        if let Some(message) = existing {
            ensure_bus_message_available(connection, &message.id, SEND_OPERATION)
                .map_err(SqlTransactionError::Domain)?;
            if message.thread_id != send.thread_id.0
                || message.kind != message_kind(&send.kind)
                || message.body != send.body
                || message.body_digest != digest
                || message.parent_message_id != send.parent_message_id.map(|id| id.0)
            {
                return Err(
                    Error::AgentBus { reason: AgentBusRejection::DuplicateKeyConflict }.into()
                );
            }
            return Ok(StoredBusSendOutcome {
                refusals: refusal_receipts(connection, &message.id)
                    .map_err(SqlTransactionError::Domain)?,
                message_id: BusMessageId(message.id),
                seq: message.seq,
                duplicate: true,
            });
        }
        diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, parent_message_id, hop_count, sent_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind::<Text, _>(&send.id.0)
            .bind::<Text, _>(&send.thread_id.0)
            .bind::<Text, _>(&send.sender_id)
            .bind::<Text, _>(provenance(&send.provenance))
            .bind::<Text, _>(message_kind(&send.kind))
            .bind::<Text, _>(&send.body)
            .bind::<Text, _>(&digest)
            .bind::<Text, _>(&send.idempotency_key)
            .bind::<Nullable<Text>, _>(send.parent_message_id.map(|id| id.0))
            .bind::<BigInt, _>(i64::from(send.hop_count))
            .bind::<BigInt, _>(send.sent_at_ms)
            .execute(connection)?;
        let row = diesel::sql_query("SELECT id, seq, thread_id, kind, body, body_digest, parent_message_id FROM bus_messages WHERE id = ?")
            .bind::<Text, _>(&send.id.0)
            .get_result::<MessageKey>(connection)?;
        let distinct_recipients: BTreeSet<&str> =
            send.recipients.iter().map(|row| row.principal_id.as_str()).collect();
        for recipient_id in distinct_recipients {
            let recipient =
                send.recipients.iter().find(|row| row.principal_id == recipient_id).ok_or_else(
                    || {
                        SqlTransactionError::Domain(bus_storage_error(
                            "recipient disappeared during outbox insert",
                        ))
                    },
                )?;
            diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, refusal_reason) VALUES (?, ?, ?, ?, ?, ?)")
                .bind::<Text, _>(new_id().map_err(SqlTransactionError::Domain)?)
                .bind::<Text, _>(&send.id.0)
                .bind::<BigInt, _>(row.seq)
                .bind::<Text, _>(&recipient.principal_id)
                .bind::<Text, _>(&recipient.state)
                .bind::<Nullable<Text>, _>(&recipient.refusal_reason)
                .execute(connection)?;
        }
        Ok(StoredBusSendOutcome {
            message_id: BusMessageId(row.id),
            seq: row.seq,
            duplicate: false,
            refusals: refusal_receipts(connection, &send.id.0)
                .map_err(SqlTransactionError::Domain)?,
        })
    })();
    unwrap_transaction(SEND_OPERATION, SQL_DATABASE_SUBJECT, outcome)
}

pub(crate) fn claim_bus_delivery(
    connection: &mut SqliteConnection,
    claim: StoredBusClaim,
    clock: &dyn BusClock,
) -> Result<Option<StoredBusDelivery>> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, CLAIM_OPERATION, |connection| {
        if claim.lease_ms == 0 {
            return Err(bus_storage_error(INVALID_TIMESTAMP).into());
        }
        let lease_ms =
            i64::try_from(claim.lease_ms).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let leased_until_ms =
            now_ms.checked_add(lease_ms).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let owner = diesel::sql_query("SELECT p.owner_instance, p.owner_fence FROM bus_principals p LEFT JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = ? AND p.retired_at_ms IS NULL AND (p.kind != 'agent_session' OR (r.state = 'running' AND p.session_id = r.resume_session_id AND p.owner_instance = r.owner_instance_id AND p.owner_fence = r.lease_fence))")
            .bind::<Text, _>(&claim.recipient_id)
            .get_result::<OwnerRow>(connection)
            .optional()?;
        let expected_fence =
            i64::try_from(claim.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        if !matches!(owner, Some(OwnerRow { owner_instance: Some(ref owner_instance), owner_fence }) if owner_instance == &claim.owner_instance && owner_fence == expected_fence)
        {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        expire_in_transaction(connection, now_ms, BUS_CLAIM_EXPIRY_BATCH_SIZE)?;
        let row = diesel::sql_query("SELECT d.id AS delivery_id, m.id AS message_id, m.seq, m.thread_id, m.sender_id, m.provenance, m.kind, m.body, m.sent_at_ms, d.recipient_id, d.attempts, d.claim_generation FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.recipient_id = ? AND (d.state = 'pending' OR (d.state = 'leased' AND d.leased_until_ms <= ? AND d.attempts < ?)) AND (? IS NULL OR d.id = ?) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?) ORDER BY d.message_seq LIMIT 1")
            .bind::<Text, _>(&claim.recipient_id)
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .bind::<Nullable<Text>, _>(&claim.delivery_id)
            .bind::<Text, _>(RETENTION_DELETE_PHASE)
            .get_result::<ClaimRow>(connection)
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let generation = row
            .claim_generation
            .checked_add(ONE)
            .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        let attempts =
            row.attempts.checked_add(ONE).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
        diesel::sql_query("UPDATE bus_deliveries SET state = 'leased', attempts = ?, claim_generation = ?, lease_owner = ?, lease_fence = ?, claimed_at_ms = ?, leased_until_ms = ? WHERE id = ?")
            .bind::<BigInt, _>(attempts)
            .bind::<BigInt, _>(generation)
            .bind::<Text, _>(&claim.owner_instance)
            .bind::<BigInt, _>(expected_fence)
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(leased_until_ms)
            .bind::<Text, _>(&row.delivery_id)
            .execute(connection)?;
        Ok(Some(StoredBusDelivery {
            delivery_id: row.delivery_id,
            seq: row.seq,
            message_id: BusMessageId(row.message_id),
            thread_id: BusThreadId(row.thread_id),
            sender_id: row.sender_id,
            provenance: parse_provenance(&row.provenance).map_err(SqlTransactionError::Domain)?,
            kind: parse_kind(&row.kind).map_err(SqlTransactionError::Domain)?,
            body: row.body,
            sent_at_ms: row.sent_at_ms,
            recipient_id: row.recipient_id,
            state: "leased".to_owned(),
            attempts: u32::try_from(attempts).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            claim_generation: u64::try_from(generation)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            leased_until_ms: Some(leased_until_ms),
        }))
    })
}

pub(crate) fn ack_bus_delivery(
    connection: &mut SqliteConnection,
    ack: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, ACK_OPERATION, |connection| {
        let stored = leased_delivery(connection, &ack)?;
        check_claim_time(&stored, now_ms)?;
        let fence = i64::try_from(ack.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(ack.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'acked', acked_at_ms = ?, lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id = ? AND recipient_id = ? AND state = 'leased' AND lease_owner = ? AND lease_fence = ? AND claim_generation = ? AND leased_until_ms > ?")
            .bind::<BigInt, _>(now_ms)
            .bind::<Text, _>(&ack.delivery_id)
            .bind::<Text, _>(&ack.recipient_id)
            .bind::<Text, _>(&ack.owner_instance)
            .bind::<BigInt, _>(fence)
            .bind::<BigInt, _>(generation)
            .bind::<BigInt, _>(now_ms)
            .execute(connection)?;
        if changed != 1 {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        Ok(())
    })
}

pub(crate) fn release_bus_delivery(
    connection: &mut SqliteConnection,
    release: StoredBusAck,
    clock: &dyn BusClock,
) -> Result<()> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, RELEASE_OPERATION, |connection| {
        let stored = leased_delivery(connection, &release)?;
        check_claim_time(&stored, now_ms)?;
        let fence =
            i64::try_from(release.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let generation = i64::try_from(release.claim_generation)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?;
        let changed = diesel::sql_query("UPDATE bus_deliveries SET state = CASE WHEN attempts >= ? THEN 'dead' ELSE 'pending' END, lease_owner = NULL, lease_fence = NULL, claimed_at_ms = NULL, leased_until_ms = NULL WHERE id = ? AND recipient_id = ? AND state = 'leased' AND lease_owner = ? AND lease_fence = ? AND claim_generation = ? AND leased_until_ms > ?")
            .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
            .bind::<Text, _>(&release.delivery_id)
            .bind::<Text, _>(&release.recipient_id)
            .bind::<Text, _>(&release.owner_instance)
            .bind::<BigInt, _>(fence)
            .bind::<BigInt, _>(generation)
            .bind::<BigInt, _>(now_ms)
            .execute(connection)?;
        if changed != 1 {
            return Err(Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into());
        }
        Ok(())
    })
}

fn clock_transaction<T>(
    connection: &mut SqliteConnection,
    now_ms: i64,
    operation: &'static str,
    action: impl FnOnce(&mut SqliteConnection) -> core::result::Result<T, SqlTransactionError>,
) -> Result<T> {
    let outcome = connection.immediate_transaction::<_, SqlTransactionError, _>(|connection| {
        advance_clock(connection, now_ms)?;
        match connection.transaction::<T, SqlTransactionError, _>(action) {
            Ok(value) => Ok(Ok(value)),
            Err(SqlTransactionError::Domain(error)) => Ok(Err(error)),
            Err(error) => Err(error),
        }
    });
    unwrap_transaction(operation, SQL_DATABASE_SUBJECT, outcome)?
}

fn leased_delivery(
    connection: &mut SqliteConnection,
    receipt: &StoredBusAck,
) -> core::result::Result<ClaimTimeRow, SqlTransactionError> {
    let row = diesel::sql_query("SELECT d.claimed_at_ms, d.leased_until_ms FROM bus_deliveries d JOIN bus_principals p ON p.id = d.recipient_id LEFT JOIN agent_runs r ON r.run_id = p.run_id WHERE d.id = ? AND d.recipient_id = ? AND d.state = 'leased' AND d.lease_owner = ? AND d.lease_fence = ? AND d.claim_generation = ? AND p.owner_instance = ? AND p.owner_fence = ? AND p.retired_at_ms IS NULL AND (p.kind != 'agent_session' OR (r.state = 'running' AND p.session_id = r.resume_session_id AND p.owner_instance = r.owner_instance_id AND p.owner_fence = r.lease_fence))")
        .bind::<Text, _>(&receipt.delivery_id)
        .bind::<Text, _>(&receipt.recipient_id)
        .bind::<Text, _>(&receipt.owner_instance)
        .bind::<BigInt, _>(i64::try_from(receipt.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .bind::<BigInt, _>(i64::try_from(receipt.claim_generation).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .bind::<Text, _>(&receipt.owner_instance)
        .bind::<BigInt, _>(i64::try_from(receipt.fence).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .get_result::<ClaimTimeRow>(connection)
        .optional()?;
    row.ok_or_else(|| Error::AgentBus { reason: AgentBusRejection::LeaseLost }.into())
}

fn check_claim_time(
    stored: &ClaimTimeRow,
    now_ms: i64,
) -> core::result::Result<(), SqlTransactionError> {
    let (Some(claimed_at_ms), Some(leased_until_ms)) =
        (stored.claimed_at_ms, stored.leased_until_ms)
    else {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClaimExpired }.into());
    };
    if now_ms < claimed_at_ms || now_ms >= leased_until_ms {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClaimExpired }.into());
    }
    Ok(())
}

fn advance_clock(
    connection: &mut SqliteConnection,
    now_ms: i64,
) -> core::result::Result<(), SqlTransactionError> {
    let row = diesel::sql_query("SELECT last_seen_ms FROM bus_clock_state WHERE singleton = ?")
        .bind::<Integer, _>(CLOCK_SINGLETON)
        .get_result::<ClockRow>(connection)?;
    if now_ms < row.last_seen_ms {
        return Err(Error::AgentBus { reason: AgentBusRejection::ClockRegression }.into());
    }
    diesel::sql_query("UPDATE bus_clock_state SET last_seen_ms = ? WHERE singleton = ?")
        .bind::<BigInt, _>(now_ms)
        .bind::<Integer, _>(CLOCK_SINGLETON)
        .execute(connection)?;
    Ok(())
}

pub(crate) fn expire_bus_leases(
    connection: &mut SqliteConnection,
    batch_limit: u32,
    clock: &dyn BusClock,
) -> Result<u32> {
    let now_ms = clock.now_ms()?;
    clock_transaction(connection, now_ms, EXPIRE_OPERATION, |connection| {
        expire_in_transaction(connection, now_ms, batch_limit)
    })
}

pub(crate) fn send_context(
    connection: &mut SqliteConnection,
    request: &StoredBusSendRequest,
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
    let sender = diesel::sql_query("SELECT p.kind, r.run_group_id FROM bus_principals p LEFT JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = ? AND p.retired_at_ms IS NULL")
        .bind::<Text, _>(sender_id.as_str())
        .get_result::<PrincipalContextRow>(connection)
        .optional()
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
        .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })?;
    let thread = diesel::sql_query(
        "SELECT kind, repository_id FROM bus_threads WHERE id = ? AND closed_at_ms IS NULL",
    )
    .bind::<Text, _>(thread_id.as_str())
    .get_result::<ThreadContextRow>(connection)
    .optional()
    .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
    .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownThread })?;
    let parent_hops = match parent_id.as_deref() {
        Some(parent_id) => {
            ensure_bus_message_available(connection, parent_id, CONTEXT_OPERATION)?;
            let row = diesel::sql_query(
                "SELECT hop_count FROM bus_messages WHERE id = ? AND thread_id = ?",
            )
            .bind::<Text, _>(parent_id)
            .bind::<Text, _>(thread_id.as_str())
            .get_result::<ParentContextRow>(connection)
            .optional()
            .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
            .ok_or(Error::AgentBus { reason: AgentBusRejection::InvalidReference })?;
            Some(u32::try_from(row.hop_count).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        }
        None => None,
    };
    let count = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_messages WHERE sender_id = ? AND sent_at_ms >= ? AND sent_at_ms <= ?")
        .bind::<Text, _>(sender_id.as_str())
        .bind::<BigInt, _>(*window_start_ms)
        .bind::<BigInt, _>(*now_ms)
        .get_result::<CountRow>(connection)
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let existing = diesel::sql_query("SELECT id, seq, thread_id, kind, body, parent_message_id FROM bus_messages WHERE sender_id = ? AND idempotency_key = ?")
        .bind::<Text, _>(sender_id.as_str())
        .bind::<Text, _>(idempotency_key.as_str())
        .get_result::<ExistingRow>(connection)
        .optional()
        .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let existing = match existing {
        Some(row) => {
            ensure_bus_message_available(connection, &row.id, CONTEXT_OPERATION)?;
            let recipients = diesel::sql_query("SELECT recipient_id FROM bus_deliveries WHERE message_id = ? ORDER BY recipient_id")
                .bind::<Text, _>(&row.id)
                .load::<RecipientIdRow>(connection)
                .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?;
            Some(StoredBusExisting {
                outcome: StoredBusSendOutcome {
                    refusals: refusal_receipts(connection, &row.id)?,
                    message_id: BusMessageId(row.id),
                    seq: row.seq,
                    duplicate: true,
                },
                thread_id: row.thread_id,
                kind: parse_kind(&row.kind)?,
                body: row.body,
                parent_message_id: row.parent_message_id,
                recipient_ids: recipients
                    .into_iter()
                    .map(|recipient| recipient.recipient_id)
                    .collect(),
            })
        }
        None => None,
    };
    if existing.is_some() {
        return Ok(StoredBusSendContext {
            sender_kind: sender.kind,
            sender_run_group: sender.run_group_id,
            thread_kind: thread.kind,
            parent_hops,
            recent_sends: u32::try_from(count.count)
                .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            existing,
            recipients: Vec::new(),
        });
    }
    let mut recipients = Vec::with_capacity(recipient_ids.len());
    for recipient_id in recipient_ids {
        let row = diesel::sql_query("SELECT p.kind AS recipient_kind, r.run_group_id, m.mode, m.pending_cap, (SELECT COUNT(*) FROM bus_deliveries d WHERE d.recipient_id = p.id AND d.state IN ('pending', 'held', 'leased')) AS queued, (SELECT COUNT(*) FROM bus_grants g WHERE g.sender_id = ? AND g.recipient_id = p.id AND (g.expires_at_ms IS NULL OR g.expires_at_ms > ?) AND ((g.scope_kind = 'human' AND ? = 'human') OR (g.scope_kind = 'thread' AND g.scope_id = ?) OR (g.scope_kind = 'repository' AND g.scope_id = ? AND g.scope_id = COALESCE(p.repository_id, r.repository_id)) OR (g.scope_kind = 'run_group' AND g.scope_id = ? AND g.scope_id = r.run_group_id))) AS grants FROM bus_principals p LEFT JOIN agent_runs r ON r.run_id = p.run_id LEFT JOIN bus_mailboxes m ON m.principal_id = p.id WHERE p.id = ? AND p.retired_at_ms IS NULL")
            .bind::<Text, _>(sender_id.as_str())
            .bind::<BigInt, _>(*now_ms)
            .bind::<Text, _>(&sender.kind)
            .bind::<Text, _>(thread_id.as_str())
            .bind::<Nullable<Text>, _>(&thread.repository_id)
            .bind::<Nullable<Text>, _>(&sender.run_group_id)
            .bind::<Text, _>(recipient_id.as_str())
            .get_result::<RecipientContextRow>(connection)
            .optional()
            .map_err(sql_err(CONTEXT_OPERATION, SQL_DATABASE_SUBJECT))?
            .ok_or(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })?;
        recipients.push(StoredBusRecipientContext {
            principal_id: recipient_id.clone(),
            kind: row.recipient_kind,
            run_group: row.run_group_id,
            mailbox_mode: row.mode,
            pending_cap: row
                .pending_cap
                .map(|value| u32::try_from(value).map_err(|_| bus_storage_error(INVALID_TIMESTAMP)))
                .transpose()?,
            queued: u32::try_from(row.queued).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            granted: row.grants > 0,
        });
    }
    Ok(StoredBusSendContext {
        sender_kind: sender.kind,
        sender_run_group: sender.run_group_id,
        thread_kind: thread.kind,
        parent_hops,
        recent_sends: u32::try_from(count.count)
            .map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
        existing,
        recipients,
    })
}

pub(crate) fn send_validated<F>(
    connection: &mut SqliteConnection,
    request: &StoredBusSendRequest,
    decide: F,
) -> Result<StoredBusSendOutcome>
where
    F: FnOnce(StoredBusSendContext) -> Result<StoredBusSendDecision>,
{
    write_transaction(connection, SEND_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let context = send_context(connection, request)?;
        match decide(context)? {
            StoredBusSendDecision::Existing(outcome) => Ok(outcome),
            StoredBusSendDecision::Send(send) => insert_bus_outbox_in_transaction(connection, send),
        }
    })
}

pub(crate) fn bus_page(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    load_bus_page(connection, recipient_id, after_seq, limit, false)
}

pub(crate) fn pending_bus_delivery_sequences(
    connection: &mut SqliteConnection,
    recipient_id: &str,
) -> Result<Vec<i64>> {
    let rows = diesel::sql_query("SELECT d.message_seq FROM bus_deliveries d WHERE d.state = 'pending' AND (d.recipient_id = ? OR EXISTS (SELECT 1 FROM bus_principals p JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = d.recipient_id AND p.kind = 'agent_session' AND p.run_id = ? AND p.session_id = r.resume_session_id AND p.retired_at_ms IS NULL)) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = d.message_id AND c.receipt_phase = ?) ORDER BY d.message_seq")
        .bind::<Text, _>(recipient_id)
        .bind::<Text, _>(recipient_id)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .load::<PendingSequenceRow>(connection)
        .map_err(sql_err(PENDING_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(rows.into_iter().map(|row| row.message_seq).collect())
}

pub(crate) fn held_bus_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    require_human(connection, human_id)?;
    load_bus_page(connection, recipient_id, after_seq, limit, true)
}

pub(crate) fn held_run_bus_page(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
) -> Result<Vec<StoredBusPageRow>> {
    write_transaction(connection, PAGE_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        require_human(connection, human_id)?;
        require_run_mailbox(connection, run_id, recipient_id)?;
        load_bus_page(connection, recipient_id, after_seq, limit, true)
    })
}

fn require_run_mailbox(
    connection: &mut SqliteConnection,
    run_id: &str,
    recipient_id: &str,
) -> Result<()> {
    let row = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = ? AND p.run_id = ? AND p.retired_at_ms IS NULL AND r.state NOT IN ('completed', 'failed', 'cancelled') AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id))")
        .bind::<Text, _>(recipient_id)
        .bind::<Text, _>(run_id)
        .get_result::<CountRow>(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if row.count == ONE {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

fn load_bus_page(
    connection: &mut SqliteConnection,
    recipient_id: &str,
    after_seq: i64,
    limit: u32,
    held_only: bool,
) -> Result<Vec<StoredBusPageRow>> {
    let rows = diesel::sql_query("SELECT d.id AS delivery_id, m.id AS message_id, m.thread_id, m.sender_id, m.kind, d.state, d.acked_at_ms, m.sent_at_ms, m.seq FROM bus_deliveries d JOIN bus_messages m ON m.id = d.message_id WHERE d.recipient_id = ? AND m.seq > ? AND ((? = 1 AND d.state = 'held') OR (? = 0 AND (d.state != 'held' OR d.recipient_id = ?))) AND NOT EXISTS (SELECT 1 FROM bus_retention_cursor c WHERE c.receipt_message_id = m.id AND c.receipt_phase = ?) ORDER BY m.seq LIMIT ?")
        .bind::<Text, _>(recipient_id)
        .bind::<BigInt, _>(after_seq)
        .bind::<Integer, _>(i32::from(held_only))
        .bind::<Integer, _>(i32::from(held_only))
        .bind::<Text, _>(GUI_PRINCIPAL_ID)
        .bind::<Text, _>(RETENTION_DELETE_PHASE)
        .bind::<BigInt, _>(i64::from(limit))
        .load::<PageRow>(connection)
        .map_err(sql_err(PAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    rows.into_iter().map(stored_page_row).collect()
}

fn stored_page_row(row: PageRow) -> Result<StoredBusPageRow> {
    validate_delivery_receipt(&row.state, row.acked_at_ms, PAGE_OPERATION)?;
    Ok(StoredBusPageRow {
        delivery_id: row.delivery_id,
        message_id: row.message_id,
        thread_id: row.thread_id,
        sender_id: row.sender_id,
        kind: parse_kind(&row.kind)?,
        state: row.state,
        sent_at_ms: row.sent_at_ms,
        seq: row.seq,
    })
}

pub(crate) fn release_held_bus_delivery(
    connection: &mut SqliteConnection,
    human_id: &str,
    delivery_id: &str,
    recipient_id: Option<&str>,
    run_id: Option<&str>,
) -> Result<Option<String>> {
    write_transaction(connection, RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        require_human(connection, human_id)?;
        let recipient_id = match (run_id, recipient_id) {
            (Some(run_id), Some(recipient_id)) => {
                require_run_mailbox(connection, run_id, recipient_id)?;
                recipient_id
            }
            (None, None) => human_id,
            _ => return Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }),
        };
        let recipient = diesel::sql_query(
            "SELECT recipient_id FROM bus_deliveries WHERE id = ? AND state = 'held' AND recipient_id = ?",
        )
        .bind::<Text, _>(delivery_id)
        .bind::<Text, _>(recipient_id)
        .get_result::<RecipientIdRow>(connection)
        .optional()
        .map_err(sql_err(RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT))?;
        if recipient.is_none() {
            return Ok(None);
        }
        let changed = diesel::sql_query(
            "UPDATE bus_deliveries SET state = 'pending' WHERE id = ? AND state = 'held' AND recipient_id = ?",
        )
        .bind::<Text, _>(delivery_id)
        .bind::<Text, _>(recipient_id)
        .execute(connection)
        .map_err(sql_err(RELEASE_HELD_OPERATION, SQL_DATABASE_SUBJECT))?;
        if changed == 1 {
            Ok(recipient.map(|row| row.recipient_id))
        } else {
            Err(bus_storage_error("held delivery changed before release"))
        }
    })
}

fn require_human(connection: &mut SqliteConnection, human_id: &str) -> Result<()> {
    let row = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals WHERE id = ? AND kind = 'human' AND retired_at_ms IS NULL")
        .bind::<Text, _>(human_id)
        .get_result::<CountRow>(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if row.count == 1 {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

pub(crate) fn set_bus_mailbox_mode(
    connection: &mut SqliteConnection,
    human_id: &str,
    principal_id: &str,
    mode: &str,
    pending_cap: u32,
    changed_at_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let changed = diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) SELECT id, ?, ?, ? FROM bus_principals WHERE id = ? AND retired_at_ms IS NULL ON CONFLICT(principal_id) DO UPDATE SET mode = excluded.mode, pending_cap = excluded.pending_cap, changed_at_ms = excluded.changed_at_ms, revision = bus_mailboxes.revision + 1")
        .bind::<Text, _>(mode)
        .bind::<BigInt, _>(i64::from(pending_cap))
        .bind::<BigInt, _>(changed_at_ms)
        .bind::<Text, _>(principal_id)
        .execute(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal })
    }
}

pub(crate) fn set_run_mailbox_mode(
    connection: &mut SqliteConnection,
    human_id: &str,
    run_id: &str,
    principal_id: &str,
    mode: &str,
    changed_at_ms: i64,
) -> Result<()> {
    require_human(connection, human_id)?;
    let changed = diesel::sql_query("UPDATE bus_mailboxes SET mode = ?, changed_at_ms = ?, revision = revision + 1 WHERE principal_id = ? AND EXISTS (SELECT 1 FROM bus_principals p JOIN agent_runs r ON r.run_id = p.run_id WHERE p.id = bus_mailboxes.principal_id AND p.run_id = ? AND p.retired_at_ms IS NULL AND r.state NOT IN ('completed', 'failed', 'cancelled') AND ((p.kind = 'agent_run' AND p.id = r.run_id) OR (p.kind = 'agent_session' AND p.session_id = r.resume_session_id)))")
        .bind::<Text, _>(mode)
        .bind::<BigInt, _>(changed_at_ms)
        .bind::<Text, _>(principal_id)
        .bind::<Text, _>(run_id)
        .execute(connection)
        .map_err(sql_err(MAILBOX_OPERATION, SQL_DATABASE_SUBJECT))?;
    if changed == BOUND_RUN_ROWS {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied })
    }
}

pub(crate) fn grant_bus_thread(
    connection: &mut SqliteConnection,
    human_id: &str,
    sender_id: &str,
    recipient_id: &str,
    thread_id: &str,
    expires_at_ms: Option<i64>,
) -> Result<()> {
    require_human(connection, human_id)?;
    let sender = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_principals WHERE id = ? AND retired_at_ms IS NULL",
    )
    .bind::<Text, _>(sender_id)
    .get_result::<CountRow>(connection)
    .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    let recipient = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_principals WHERE id = ? AND retired_at_ms IS NULL",
    )
    .bind::<Text, _>(recipient_id)
    .get_result::<CountRow>(connection)
    .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    if sender.count != 1 || recipient.count != 1 {
        return Err(Error::AgentBus { reason: AgentBusRejection::UnknownPrincipal });
    }
    let thread = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_threads WHERE id = ? AND closed_at_ms IS NULL",
    )
    .bind::<Text, _>(thread_id)
    .get_result::<CountRow>(connection)
    .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    if thread.count != 1 {
        return Err(Error::AgentBus { reason: AgentBusRejection::UnknownThread });
    }
    diesel::sql_query("INSERT INTO bus_grants (sender_id, recipient_id, scope_kind, scope_id, expires_at_ms) VALUES (?, ?, 'thread', ?, ?) ON CONFLICT(sender_id, recipient_id, scope_kind, scope_id) DO UPDATE SET expires_at_ms = excluded.expires_at_ms")
        .bind::<Text, _>(sender_id)
        .bind::<Text, _>(recipient_id)
        .bind::<Text, _>(thread_id)
        .bind::<Nullable<BigInt>, _>(expires_at_ms)
        .execute(connection)
        .map_err(sql_err(GRANT_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(())
}

pub(crate) fn sweep_bus_retention(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
) -> Result<StoredBusRetentionOutcome> {
    write_transaction(connection, RETENTION_OPERATION, SQL_DATABASE_SUBJECT, |connection| {
        let cursor = diesel::sql_query("SELECT sent_at_ms, seq, high_water_sent_at_ms, high_water_seq, receipt_message_id, receipt_id, receipt_phase, receipt_eligible FROM bus_retention_cursor WHERE singleton = ?")
        .bind::<Integer, _>(RETENTION_CURSOR_SINGLETON)
        .get_result::<RetentionCycleRow>(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        if cursor.receipt_phase.is_some() {
            return sweep_large_retention_message(connection, cutoff_ms, &cursor);
        }
        if cursor.receipt_message_id.is_some()
            || cursor.receipt_id.is_some()
            || cursor.receipt_eligible != RETENTION_ELIGIBLE
        {
            return Err(retention_cursor_error());
        }
        let mut start = (cursor.sent_at_ms, cursor.seq);
        let mut high_water = match (cursor.high_water_sent_at_ms, cursor.high_water_seq) {
            (Some(sent_at_ms), Some(seq)) => (sent_at_ms, seq),
            (None, None) => {
                start = (RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ);
                match retention_high_water(connection, cutoff_ms)? {
                    Some(high_water) => high_water,
                    None => {
                        return Ok(StoredBusRetentionOutcome {
                            deleted: 0,
                            recipients: Vec::new(),
                        });
                    }
                }
            }
            _ => return Err(retention_cursor_error()),
        };
        let mut candidates = retention_candidates(connection, cutoff_ms, start, high_water)?;
        if candidates.is_empty() {
            start = (RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ);
            high_water = match retention_high_water(connection, cutoff_ms)? {
                Some(high_water) => high_water,
                None => {
                    return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
                }
            };
            candidates = retention_candidates(connection, cutoff_ms, start, high_water)?;
        }
        let Some(last) = candidates.last() else {
            return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
        };
        let limit = i64::from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD);
        let receipts = diesel::sql_query("SELECT m.sent_at_ms, m.seq, d.state, d.acked_at_ms FROM bus_messages m CROSS JOIN bus_deliveries d ON d.message_id = m.id WHERE (m.sent_at_ms, m.seq) > (?, ?) AND (m.sent_at_ms, m.seq) <= (?, ?) ORDER BY m.sent_at_ms, m.seq, d.id LIMIT ?")
            .bind::<BigInt, _>(start.0)
            .bind::<BigInt, _>(start.1)
            .bind::<BigInt, _>(last.sent_at_ms)
            .bind::<BigInt, _>(last.seq)
            .bind::<BigInt, _>(limit)
            .load::<RetentionMessageReceiptRow>(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let end = if let Some(overflow) = receipts.get(BUS_RETENTION_BATCH_SIZE as usize) {
            match candidates
                .iter()
                .take_while(|candidate| {
                    (candidate.sent_at_ms, candidate.seq) < (overflow.sent_at_ms, overflow.seq)
                })
                .last()
            {
                Some(candidate) => (candidate.sent_at_ms, candidate.seq),
                None => {
                    let first = candidates.first().ok_or_else(retention_cursor_error)?;
                    update_retention_cursor(
                        connection,
                        start,
                        Some(high_water),
                        Some(&first.id),
                        None,
                        Some(RETENTION_SCAN_PHASE),
                        RETENTION_ELIGIBLE,
                    )?;
                    return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
                }
            }
        } else {
            (last.sent_at_ms, last.seq)
        };
        for receipt in receipts.iter().filter(|receipt| (receipt.sent_at_ms, receipt.seq) <= end) {
            validate_delivery_receipt(&receipt.state, receipt.acked_at_ms, RETENTION_OPERATION)?;
        }
        let receipts = diesel::sql_query("SELECT d.recipient_id, d.state, d.acked_at_ms FROM bus_messages m CROSS JOIN bus_deliveries d ON d.message_id = m.id WHERE (m.sent_at_ms, m.seq) > (?, ?) AND (m.sent_at_ms, m.seq) <= (?, ?) AND NOT EXISTS (SELECT 1 FROM bus_deliveries held WHERE held.message_id = m.id AND (held.state IN ('pending', 'held', 'leased', 'dead') OR (held.state = 'acked' AND held.acked_at_ms >= ?))) AND NOT EXISTS (SELECT 1 FROM bus_messages child WHERE child.parent_message_id = m.id) LIMIT ?")
        .bind::<BigInt, _>(start.0)
        .bind::<BigInt, _>(start.1)
        .bind::<BigInt, _>(end.0)
        .bind::<BigInt, _>(end.1)
        .bind::<BigInt, _>(cutoff_ms)
        .bind::<BigInt, _>(limit)
        .load::<RetentionReceiptRow>(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let mut recipients = BTreeSet::new();
        for receipt in receipts {
            validate_delivery_receipt(&receipt.state, receipt.acked_at_ms, RETENTION_OPERATION)?;
            recipients.insert(receipt.recipient_id);
        }
        let changed = diesel::sql_query("DELETE FROM bus_messages WHERE seq IN (SELECT m.seq FROM bus_messages m WHERE (m.sent_at_ms, m.seq) > (?, ?) AND (m.sent_at_ms, m.seq) <= (?, ?) AND EXISTS (SELECT 1 FROM bus_deliveries d WHERE d.message_id = m.id) AND NOT EXISTS (SELECT 1 FROM bus_deliveries d WHERE d.message_id = m.id AND (d.state IN ('pending', 'held', 'leased', 'dead') OR (d.state = 'acked' AND d.acked_at_ms >= ?))) AND NOT EXISTS (SELECT 1 FROM bus_messages child WHERE child.parent_message_id = m.id))")
        .bind::<BigInt, _>(start.0)
        .bind::<BigInt, _>(start.1)
        .bind::<BigInt, _>(end.0)
        .bind::<BigInt, _>(end.1)
        .bind::<BigInt, _>(cutoff_ms)
        .execute(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
        let (next_start, next_high_water) = if end == high_water {
            ((RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ), None)
        } else {
            (end, Some(high_water))
        };
        update_retention_cursor(
            connection,
            next_start,
            next_high_water,
            None,
            None,
            None,
            RETENTION_ELIGIBLE,
        )?;
        Ok(StoredBusRetentionOutcome {
            deleted: u32::try_from(changed).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?,
            recipients: recipients.into_iter().collect(),
        })
    })
}

fn retention_candidates(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
    start: (i64, i64),
    high_water: (i64, i64),
) -> Result<Vec<RetentionCandidateRow>> {
    diesel::sql_query("SELECT id, sent_at_ms, seq FROM bus_messages WHERE (sent_at_ms, seq) > (?, ?) AND (sent_at_ms, seq) <= (?, ?) AND sent_at_ms < ? ORDER BY sent_at_ms, seq LIMIT ?")
        .bind::<BigInt, _>(start.0)
        .bind::<BigInt, _>(start.1)
        .bind::<BigInt, _>(high_water.0)
        .bind::<BigInt, _>(high_water.1)
        .bind::<BigInt, _>(cutoff_ms)
        .bind::<BigInt, _>(i64::from(BUS_RETENTION_BATCH_SIZE + RETENTION_RECEIPT_LOOKAHEAD))
        .load::<RetentionCandidateRow>(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_high_water(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
) -> Result<Option<(i64, i64)>> {
    diesel::sql_query("SELECT sent_at_ms, seq FROM bus_messages WHERE sent_at_ms < ? ORDER BY sent_at_ms DESC, seq DESC LIMIT 1")
        .bind::<BigInt, _>(cutoff_ms)
        .get_result::<RetentionCursorRow>(connection)
        .optional()
        .map(|row| row.map(|row| (row.sent_at_ms, row.seq)))
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_cursor_error() -> Error {
    sql_failure(RETENTION_OPERATION, SQL_DATABASE_SUBJECT, INVALID_RETENTION_CURSOR.to_owned())
}

fn update_retention_cursor(
    connection: &mut SqliteConnection,
    start: (i64, i64),
    high_water: Option<(i64, i64)>,
    message_id: Option<&str>,
    receipt_id: Option<&str>,
    phase: Option<&str>,
    eligible: i32,
) -> Result<()> {
    let updated = diesel::sql_query("UPDATE bus_retention_cursor SET sent_at_ms = ?, seq = ?, high_water_sent_at_ms = ?, high_water_seq = ?, receipt_message_id = ?, receipt_id = ?, receipt_phase = ?, receipt_eligible = ? WHERE singleton = ?")
        .bind::<BigInt, _>(start.0)
        .bind::<BigInt, _>(start.1)
        .bind::<Nullable<BigInt>, _>(high_water.map(|boundary| boundary.0))
        .bind::<Nullable<BigInt>, _>(high_water.map(|boundary| boundary.1))
        .bind::<Nullable<Text>, _>(message_id)
        .bind::<Nullable<Text>, _>(receipt_id)
        .bind::<Nullable<Text>, _>(phase)
        .bind::<Integer, _>(eligible)
        .bind::<Integer, _>(RETENTION_CURSOR_SINGLETON)
        .execute(connection)
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    if updated != RETENTION_CURSOR_ROW_COUNT {
        return Err(sql_failure(
            RETENTION_OPERATION,
            SQL_DATABASE_SUBJECT,
            "bus retention cursor changed during sweep".to_owned(),
        ));
    }
    Ok(())
}

fn advance_retention_cursor(
    connection: &mut SqliteConnection,
    end: (i64, i64),
    high_water: (i64, i64),
) -> Result<()> {
    let (start, high_water) = if end == high_water {
        ((RETENTION_CURSOR_START_SENT_AT_MS, RETENTION_CURSOR_START_SEQ), None)
    } else {
        (end, Some(high_water))
    };
    update_retention_cursor(connection, start, high_water, None, None, None, RETENTION_ELIGIBLE)
}

fn retention_delivery_page(
    connection: &mut SqliteConnection,
    message_id: &str,
    after_id: Option<&str>,
    limit: u32,
) -> Result<Vec<RetentionDeliveryRow>> {
    match after_id {
        Some(after_id) => diesel::sql_query("SELECT id, recipient_id, state, acked_at_ms FROM bus_deliveries WHERE message_id = ? AND id > ? ORDER BY id LIMIT ?")
            .bind::<Text, _>(message_id)
            .bind::<Text, _>(after_id)
            .bind::<BigInt, _>(i64::from(limit))
            .load::<RetentionDeliveryRow>(connection),
        None => diesel::sql_query("SELECT id, recipient_id, state, acked_at_ms FROM bus_deliveries WHERE message_id = ? ORDER BY id LIMIT ?")
            .bind::<Text, _>(message_id)
            .bind::<BigInt, _>(i64::from(limit))
            .load::<RetentionDeliveryRow>(connection),
    }
    .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))
}

fn retention_receipt_eligible(receipt: &RetentionDeliveryRow, cutoff_ms: i64) -> bool {
    receipt.state == "refused"
        || (receipt.state == "acked" && receipt.acked_at_ms.is_some_and(|at_ms| at_ms < cutoff_ms))
}

fn retention_has_children(connection: &mut SqliteConnection, message_id: &str) -> Result<bool> {
    let row = diesel::sql_query(
        "SELECT EXISTS(SELECT 1 FROM bus_messages WHERE parent_message_id = ? LIMIT 1) AS count",
    )
    .bind::<Text, _>(message_id)
    .get_result::<CountRow>(connection)
    .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    Ok(row.count != 0)
}

fn sweep_large_retention_message(
    connection: &mut SqliteConnection,
    cutoff_ms: i64,
    cursor: &RetentionCycleRow,
) -> Result<StoredBusRetentionOutcome> {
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
    let message = diesel::sql_query("SELECT sent_at_ms, seq FROM bus_messages WHERE id = ?")
        .bind::<Text, _>(message_id)
        .get_result::<RetentionCursorRow>(connection)
        .optional()
        .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
    let Some(message) = message else {
        update_retention_cursor(
            connection,
            (cursor.sent_at_ms, cursor.seq),
            Some(high_water),
            None,
            None,
            None,
            RETENTION_ELIGIBLE,
        )?;
        return Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() });
    };
    let end = (message.sent_at_ms, message.seq);
    if end <= (cursor.sent_at_ms, cursor.seq) || end > high_water || message.sent_at_ms >= cutoff_ms
    {
        return Err(retention_cursor_error());
    }
    match cursor.receipt_phase.as_deref() {
        Some(RETENTION_SCAN_PHASE) => {
            let receipts = retention_delivery_page(
                connection,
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
            if receipts.len() > BUS_RETENTION_BATCH_SIZE as usize {
                let last = batch.last().ok_or_else(retention_cursor_error)?;
                update_retention_cursor(
                    connection,
                    (cursor.sent_at_ms, cursor.seq),
                    Some(high_water),
                    Some(message_id),
                    Some(&last.id),
                    Some(RETENTION_SCAN_PHASE),
                    if eligible { RETENTION_ELIGIBLE } else { RETENTION_INELIGIBLE },
                )?;
            } else if eligible && !retention_has_children(connection, message_id)? {
                update_retention_cursor(
                    connection,
                    (cursor.sent_at_ms, cursor.seq),
                    Some(high_water),
                    Some(message_id),
                    None,
                    Some(RETENTION_DELETE_PHASE),
                    RETENTION_ELIGIBLE,
                )?;
            } else {
                advance_retention_cursor(connection, end, high_water)?;
            }
            Ok(StoredBusRetentionOutcome { deleted: 0, recipients: Vec::new() })
        }
        Some(RETENTION_DELETE_PHASE)
            if cursor.receipt_id.is_none() && cursor.receipt_eligible == RETENTION_ELIGIBLE =>
        {
            let receipts =
                retention_delivery_page(connection, message_id, None, BUS_RETENTION_BATCH_SIZE)?;
            for receipt in &receipts {
                validate_delivery_receipt(
                    &receipt.state,
                    receipt.acked_at_ms,
                    RETENTION_OPERATION,
                )?;
            }
            if receipts.iter().any(|receipt| !retention_receipt_eligible(receipt, cutoff_ms))
                || retention_has_children(connection, message_id)?
            {
                return Err(retention_cursor_error());
            }
            let mut recipients = BTreeSet::new();
            if let Some(last) = receipts.last() {
                for receipt in &receipts {
                    recipients.insert(receipt.recipient_id.clone());
                }
                let changed = diesel::sql_query(
                    "DELETE FROM bus_deliveries WHERE message_id = ? AND id <= ?",
                )
                .bind::<Text, _>(message_id)
                .bind::<Text, _>(&last.id)
                .execute(connection)
                .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
                if changed != receipts.len() {
                    return Err(retention_cursor_error());
                }
            }
            let remaining = diesel::sql_query(
                "SELECT EXISTS(SELECT 1 FROM bus_deliveries WHERE message_id = ? LIMIT 1) AS count",
            )
            .bind::<Text, _>(message_id)
            .get_result::<CountRow>(connection)
            .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
            let deleted = if remaining.count == 0 {
                let changed = diesel::sql_query("DELETE FROM bus_messages WHERE id = ?")
                    .bind::<Text, _>(message_id)
                    .execute(connection)
                    .map_err(sql_err(RETENTION_OPERATION, SQL_DATABASE_SUBJECT))?;
                if changed != RETENTION_CURSOR_ROW_COUNT {
                    return Err(retention_cursor_error());
                }
                advance_retention_cursor(connection, end, high_water)?;
                1
            } else {
                0
            };
            Ok(StoredBusRetentionOutcome { deleted, recipients: recipients.into_iter().collect() })
        }
        _ => Err(retention_cursor_error()),
    }
}

fn expire_in_transaction(
    connection: &mut SqliteConnection,
    now_ms: i64,
    batch_limit: u32,
) -> core::result::Result<u32, SqlTransactionError> {
    let limit = i64::from(batch_limit.min(BUS_CLAIM_EXPIRY_BATCH_SIZE));
    let dead = diesel::sql_query("UPDATE bus_deliveries SET state = 'dead', lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id IN (SELECT id FROM bus_deliveries WHERE state = 'leased' AND attempts >= ? AND leased_until_ms <= ? ORDER BY leased_until_ms LIMIT ?)")
        .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(limit)
        .execute(connection)?;
    let remaining = limit
        .checked_sub(i64::try_from(dead).map_err(|_| bus_storage_error(INVALID_TIMESTAMP))?)
        .ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    let changed = diesel::sql_query("UPDATE bus_deliveries SET state = 'pending', lease_owner = NULL, lease_fence = NULL, leased_until_ms = NULL WHERE id IN (SELECT id FROM bus_deliveries WHERE state = 'leased' AND attempts < ? AND leased_until_ms <= ? ORDER BY leased_until_ms LIMIT ?)")
        .bind::<BigInt, _>(i64::from(BUS_DELIVERY_MAX_ATTEMPTS))
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(remaining)
        .execute(connection)?;
    let total = dead.checked_add(changed).ok_or_else(|| bus_storage_error(INVALID_TIMESTAMP))?;
    u32::try_from(total).map_err(|_| bus_storage_error(INVALID_TIMESTAMP).into())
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
        ("acked", Some(at_ms)) if at_ms >= 0 => Ok(()),
        ("pending" | "held" | "leased" | "dead" | "refused", None) => Ok(()),
        _ => Err(sql_failure(operation, SQL_DATABASE_SUBJECT, INVALID_DELIVERY_RECEIPT.to_owned())),
    }
}

fn bus_storage_error(detail: &str) -> Error {
    sql_failure(CLAIM_OPERATION, SQL_DATABASE_SUBJECT, detail.to_owned())
}
